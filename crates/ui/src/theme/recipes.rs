use super::surface::*;
use gpui::{Hsla, Pixels};

pub struct Recipes {
    pub app: Look,
    pub focus: Stroke,
    /// The ring around a picked swatch or card. Green is left to keyboard focus.
    pub selected: Stroke,
    pub button: ButtonRecipe,
    pub toolbar: ToolbarRecipe,
    pub menu: MenuRecipe,
    pub popover: Surface,
    pub dialog: DialogRecipe,
    pub sheet: SheetRecipe,
    pub tooltip: TooltipRecipe,
    pub toast: ToastRecipe,
    pub switch: SwitchRecipe,
    pub check: CheckRecipe,
    pub segmented: SegmentedRecipe,
    pub field: FieldRecipe,
    pub slider: SliderRecipe,
    pub kbd: Look,
    pub chip: ChipRecipe,
    pub tag: States<Look>,
    pub tabs: TabsRecipe,
    pub card: Surface,
    pub row: RowRecipe,
    pub separator: Hsla,
    pub scroll: ScrollRecipe,
    pub link: Stroke,
    pub text: TextRecipe,
}

pub struct TextRecipe {
    pub display: TextStyle,
    pub display_compact: TextStyle,
    pub page_title: TextStyle,
    pub title: TextStyle,
    pub heading: TextStyle,
    pub strong: TextStyle,
    pub eyebrow: TextStyle,
    pub action: TextStyle,
    pub label: TextStyle,
    pub lead: TextStyle,
    pub muted: TextStyle,
    pub caption: TextStyle,
    pub mono: TextStyle,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonVariant {
    Default,
    Outline,
    Secondary,
    Ghost,
    Destructive,
    Link,
}

pub struct ButtonRecipe {
    pub variants: [States<Look>; 6],
}

impl ButtonRecipe {
    pub fn variant(&self, v: ButtonVariant) -> &States<Look> {
        &self.variants[v as usize]
    }
}

pub struct ChipRecipe {
    pub neutral: Look,
    pub accent: Look,
    pub destructive: Look,
    pub success: Look,
}

pub struct ToolbarRecipe {
    pub surface: Surface,
    pub item: States<Look>,
    pub item_size: Pixels,
    pub pad: Pixels,
}

pub struct MenuRecipe {
    pub surface: Surface,
    pub pad: Pixels,
    pub item: States<Look>,
    pub destructive: States<Look>,
    pub item_radius: Pixels,
    pub label: TextStyle,
    pub shortcut: TextStyle,
    pub marker: Marker,
    pub min_width: Pixels,
}

pub struct DialogRecipe {
    pub surface: Surface,
    pub title: TextStyle,
    pub description: TextStyle,
    pub scrim: Hsla,
    pub width: Pixels,
}

pub struct SheetRecipe {
    pub surface: Surface,
    pub handle: Hsla,
}

pub struct TooltipRecipe {
    pub look: Look,
    pub kbd: Look,
}

pub struct ToastRecipe {
    pub surface: Surface,
    pub text: TextStyle,
    pub error: Hsla,
    pub success: Hsla,
}

pub struct SwitchRecipe {
    pub thumb: ThumbShape,
    pub track_on: Surface,
    pub track_off: Surface,
    pub thumb_on: Surface,
    pub thumb_off: Surface,
    pub width: Pixels,
    pub height: Pixels,
    pub thumb_w: Pixels,
    pub thumb_h: Pixels,
    pub pad: Pixels,
}

pub struct CheckRecipe {
    pub off: Surface,
    pub on: Surface,
    pub mark: Hsla,
    pub size: Pixels,
}

pub struct SegmentedRecipe {
    pub track: Surface,
    pub item: States<Look>,
    pub pad: Pixels,
}

pub struct FieldRecipe {
    pub shape: FieldShape,
    pub surface: States<Surface>,
    pub text: TextStyle,
    pub placeholder: Hsla,
    pub label: TextStyle,
    pub halo: Stroke,
    pub caret: Hsla,
    pub selection: Hsla,
}

pub struct SliderRecipe {
    pub track: Surface,
    pub fill: Hsla,
    pub thumb: Surface,
    pub thickness: Pixels,
    pub thumb_size: Pixels,
}

pub struct TabsRecipe {
    pub list: Surface,
    pub item: States<Look>,
    pub marker: Marker,
}

pub struct RowRecipe {
    pub item: States<Look>,
    pub marker: Marker,
}

pub struct ScrollRecipe {
    pub thumb: Hsla,
    pub width: Pixels,
}
