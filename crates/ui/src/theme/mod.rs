mod myelin;

use gpui::{
    App, BoxShadow, FontWeight, Global, Hsla, Pixels, SharedString, Styled, Subscription, Window,
    WindowAppearance,
    linear_color_stop, linear_gradient, px,
};
use std::sync::Arc;

pub use myelin::{dark, light};

use crate::Layout;

pub struct Theme {
    pub name: &'static str,
    pub dark: bool,
    pub tokens: Tokens,
    pub recipes: Recipes,
}

struct Current(Arc<Theme>);
impl Global for Current {}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Light,
    Dark,
    System,
}

struct ModeState {
    mode: Mode,
    _follow: Option<Subscription>,
}
impl Global for ModeState {}

impl Theme {
    pub fn get(cx: &App) -> Arc<Theme> {
        cx.global::<Current>().0.clone()
    }

    pub(crate) fn install(cx: &mut App) {
        cx.set_global(Current(Arc::new(light())));
    }

    pub fn set(theme: Arc<Theme>, cx: &mut App) {
        cx.set_global(Current(theme));
        cx.refresh_windows();
    }

    fn resolve(mode: Mode, appearance: WindowAppearance) -> Theme {
        match mode {
            Mode::Light => light(),
            Mode::Dark => dark(),
            Mode::System => match appearance {
                WindowAppearance::Dark | WindowAppearance::VibrantDark => dark(),
                _ => light(),
            },
        }
    }

    pub fn mode(cx: &App) -> Mode {
        cx.try_global::<ModeState>().map_or(Mode::Light, |m| m.mode)
    }

    // ponytail: one appearance subscription per app, kept for the window that last set the mode.
    pub fn set_mode(mode: Mode, window: &mut Window, cx: &mut App) {
        Self::set(Arc::new(Self::resolve(mode, window.appearance())), cx);
        let follow = (mode == Mode::System).then(|| {
            window.observe_window_appearance(move |window, cx| Self::set(Arc::new(Self::resolve(mode, window.appearance())), cx))
        });
        cx.set_global(ModeState { mode, _follow: follow });
    }

    pub fn space(&self, layout: Layout) -> &Space {
        if layout.touch() { &self.tokens.touch } else { &self.tokens.space }
    }
}

pub struct Tokens {
    pub palette: Palette,
    pub fonts: Fonts,
    pub text: TypeScale,
    pub radius: Radii,
    pub space: Space,
    pub touch: Space,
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
    pub edge: Hsla,
    pub highlight: Hsla,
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
pub enum Family {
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

/// Control heights and gaps; `touch` keeps the same fields with 44 px hit targets.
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
        Self { x: px(0.), y: px(y), blur: px(blur), spread: px(spread), color, inset: false }
    }

    pub fn edge(y: f32, color: Hsla) -> Self {
        Self::drop(y, 0., 0., color)
    }

    pub fn inset(y: f32, color: Hsla) -> Self {
        Self { inset: true, ..Self::drop(y, 0., 0., color) }
    }

    pub fn ring(spread: f32, color: Hsla) -> Self {
        Self::drop(0., 0., spread, color)
    }

    pub(crate) fn to_gpui(&self) -> BoxShadow {
        let s = BoxShadow::new(self.x, self.y, self.color).blur_radius(self.blur).spread_radius(self.spread);
        if self.inset { s.inset() } else { s }
    }
}

pub struct Shadows {
    pub elevated: Vec<Shadow>,
    pub ambient: Vec<Shadow>,
    pub thumb: Vec<Shadow>,
}

pub struct MotionTokens {
    pub fast_ms: u64,
    pub base_ms: u64,
    pub slide: Pixels,
}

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
        Self { width: px(width), style: LineStyle::Solid, color }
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
        Self { fill, border: Stroke::none(), radius, shadows: Vec::new() }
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
    pub family: Family,
    pub size: Pixels,
    pub weight: FontWeight,
    pub italic: bool,
    pub upper: bool,
    pub tracking: Pixels,
    pub color: Hsla,
}

impl TextStyle {
    pub fn new(family: Family, size: Pixels, weight: FontWeight, color: Hsla) -> Self {
        Self { family, size, weight, italic: false, upper: false, tracking: px(0.), color }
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
        Self { rest: v.clone(), hover: v.clone(), active: v.clone(), focus: v.clone(), disabled: v.clone(), selected: v }
    }
}

/// How the active item is marked: a tinted fill, a small capsule beside or under it, or an underline.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Fill,
    Segment,
    Underline,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Thumb {
    Circle,
    Capsule,
    Square,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Filled,
    Boxed,
    Underline,
}

#[derive(Clone)]
pub struct Marker {
    pub kind: Mark,
    pub color: Hsla,
    pub long: Pixels,
    pub short: Pixels,
}

pub struct Recipes {
    pub app: Look,
    pub focus: Stroke,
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
pub enum Variant {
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
    pub fn variant(&self, v: Variant) -> &States<Look> {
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
    pub marker: Marker,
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
    pub action: TextStyle,
    pub marker: Marker,
    pub error: Hsla,
    pub success: Hsla,
    pub info: Hsla,
}

pub struct SwitchRecipe {
    pub thumb: Thumb,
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
    pub shape: Field,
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

impl Theme {
    pub fn font(&self, f: Family) -> SharedString {
        match f {
            Family::Ui => self.tokens.fonts.ui.clone(),
            Family::Heading => self.tokens.fonts.heading.clone(),
            Family::Mono => self.tokens.fonts.mono.clone(),
        }
    }

    pub fn text<S: Styled>(&self, s: S, t: &TextStyle) -> S {
        let mut s = s.font_family(self.font(t.family)).text_size(t.size).font_weight(t.weight).text_color(t.color);
        if t.italic {
            s = s.italic();
        }
        if t.upper {
            s = s.text_transform(gpui::TextTransform::Uppercase);
        }
        if t.tracking != px(0.) {
            s = s.letter_spacing(t.tracking);
        }
        s
    }

    pub fn surface<S: Styled>(s: S, f: &Surface) -> S {
        let s = Self::paint(s, f);
        s.rounded(f.radius)
    }

    /// Fill, border colour and shadows only: what hover, press and selection change.
    pub fn paint<S: Styled>(mut s: S, f: &Surface) -> S {
        s = match &f.fill {
            Fill::None => s.bg(gpui::transparent_black()),
            Fill::Solid(c) => s.bg(*c),
            Fill::Vertical(a, b) => s.bg(linear_gradient(0., linear_color_stop(*a, 0.), linear_color_stop(*b, 1.))),
        };
        s = s.border(f.border.width).border_color(f.border.color).shadow(f.shadows.iter().map(Shadow::to_gpui).collect());
        if f.border.style == LineStyle::Dashed {
            s = s.border_dashed();
        }
        s
    }

    pub fn look<S: Styled>(&self, s: S, l: &Look) -> S {
        self.text(Self::surface(s, &l.surface), &l.text)
    }

    pub fn state<S: Styled>(s: S, l: &Look) -> S {
        Self::paint(s, &l.surface).text_color(l.text.color)
    }
}
