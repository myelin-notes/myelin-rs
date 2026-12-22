use std::{cell::Cell, rc::Rc};

use gpui::{
    App, ColorExt, Div, Hsla, MouseButton, Role, SharedString, Window, div, prelude::*, px,
};
use serde_json::{Value, json};

/// What a control asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum TextEdit {
    Bold(bool),
    Italic(bool),
    Underline(bool),
    Family(Option<SharedString>),
    Size(u16),
    /// `None` is the theme ink.
    Color(Option<[u8; 3]>),
}

/// The pin's `TEXT_FONTS`.
pub const BOX_FONTS: [&str; 13] = [
    "Inter",
    "Roboto",
    "Open Sans",
    "Lato",
    "Poppins",
    "Newsreader",
    "Playfair Display",
    "Merriweather",
    "Lora",
    "JetBrains Mono",
    "Fira Code",
    "Caveat",
    "Kalam",
];

/// The pin's `TEXT_COLORS` after the theme ink.
pub const BOX_COLORS: [[u8; 3]; 7] = [
    [0x64, 0x74, 0x8b],
    [0x1c, 0x27, 0x38],
    [0x3b, 0x82, 0xf6],
    [0xef, 0x44, 0x44],
    [0x05, 0x96, 0x69],
    [0xf5, 0x9e, 0x0b],
    [0x8b, 0x5c, 0xf6],
];

/// The page font choices the pin stores; `None` is the page's own.
pub const SERIF: &str = "ui-serif, Georgia, \"Times New Roman\", serif";
pub const MONO_STACK: &str =
    "ui-monospace, SFMono-Regular, Menlo, \"JetBrains Mono\", monospace";

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Menu {
    #[default]
    Closed,
    Font,
    Color,
}

pub struct Controls {
    /// What the font button reads.
    pub family: SharedString,
    pub fonts: Vec<(SharedString, Option<SharedString>)>,
    pub size: u16,
    /// Smallest, largest, step.
    pub sizes: (u16, u16, u16),
    pub color: Hsla,
    pub colors: Vec<(Option<[u8; 3]>, Hsla)>,
    pub menu: Rc<Cell<Menu>>,
    pub ink: Hsla,
    pub paper: Hsla,
}

type Run = Rc<dyn Fn(TextEdit, &mut Window, &mut App)>;

pub fn srgb([r, g, b]: [u8; 3]) -> Hsla {
    gpui::rgb_to_hsla(gpui::Rgba::new(
        f32::from(r) / 255.0,
        f32::from(g) / 255.0,
        f32::from(b) / 255.0,
        1.0,
    ))
}

/// A toolbar button that leaves the text focused.
pub fn button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    text: impl Into<SharedString>,
    on: bool,
    ink: Hsla,
    run: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Stateful<Div> {
    let button = ui::named(div(), Role::Button, id, label)
        .aria_selected(on)
        .px(px(7.0))
        .py(px(3.0))
        .rounded(px(5.0))
        .text_size(px(13.0))
        .text_color(ink)
        .cursor_pointer()
        .when(on, |b| b.bg(ink.opacity(0.15)))
        .child(text.into());
    pressable(button, run)
}

/// Runs on press, leaving the focus where it is, and on a screen reader's click.
pub fn pressable(
    el: gpui::Stateful<Div>,
    run: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Stateful<Div> {
    let run = Rc::new(run);
    let spoken = run.clone();
    el.on_mouse_down(MouseButton::Left, move |_, window, cx| {
        window.prevent_default();
        cx.stop_propagation();
        run(window, cx);
    })
    .on_a11y_action(gpui::accesskit::Action::Click, move |_, window, cx| {
        spoken(window, cx)
    })
}

impl Controls {
    pub fn append_to<E: ParentElement>(self, bar: E, cx: &App, run: Run) -> E {
        let Controls {
            family,
            fonts,
            size,
            sizes: (min, max, step),
            color,
            colors,
            menu,
            ink,
            paper,
        } = self;
        let toggle = |to: Menu| {
            let menu = menu.clone();
            move |window: &mut Window, _: &mut App| {
                menu.set(if menu.get() == to { Menu::Closed } else { to });
                window.refresh();
            }
        };
        let step_to = |id: &'static str, sign: &'static str, next: u16| {
            let run = run.clone();
            let label = ui::t!(cx, canvas.toolOptions.fontSize);
            button(
                id,
                format!("{label} {sign}"),
                sign,
                false,
                ink,
                move |w, cx| run(TextEdit::Size(next), w, cx),
            )
        };
        let font = div().relative().child(button(
            "text-font",
            ui::t!(cx, canvas.textFormatting.font),
            family,
            menu.get() == Menu::Font,
            ink,
            toggle(Menu::Font),
        ));
        let swatch = button(
            "text-color",
            ui::t!(cx, canvas.textFormatting.color),
            "A",
            menu.get() == Menu::Color,
            color,
            toggle(Menu::Color),
        );
        let drop = |id: &'static str| {
            div()
                .id(id)
                .absolute()
                .top(px(26.0))
                .left_0()
                .p(px(4.0))
                .rounded(px(8.0))
                .bg(paper)
                .border_1()
                .border_color(ink.opacity(0.15))
                .occlude()
        };
        let font = font.when(menu.get() == Menu::Font, |d| {
            let rows = fonts.into_iter().enumerate().map(|(i, (label, value))| {
                let (run, menu) = (run.clone(), menu.clone());
                let on = move |w: &mut Window, cx: &mut App| {
                    menu.set(Menu::Closed);
                    run(TextEdit::Family(value.clone()), w, cx);
                };
                let id = ("text-font-row", i);
                button(id, label.clone(), label, false, ink, on).whitespace_nowrap()
            });
            d.child(
                drop("text-font-menu")
                    .max_h(px(240.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(rows),
            )
        });
        let picker = div()
            .relative()
            .child(swatch)
            .when(menu.get() == Menu::Color, |d| {
                let label = |i| ui::t!(cx, canvas.toolOptions.swatch, index = i);
                let rows = colors.into_iter().enumerate().map(|(i, (value, shown))| {
                    let (run, menu) = (run.clone(), menu.clone());
                    let on = move |w: &mut Window, cx: &mut App| {
                        menu.set(Menu::Closed);
                        run(TextEdit::Color(value), w, cx);
                    };
                    button(("text-swatch", i), label(i), "", false, ink, on)
                        .size(px(18.0))
                        .bg(shown)
                });
                d.child(
                    drop("text-color-menu")
                        .w(px(150.0))
                        .flex()
                        .flex_wrap()
                        .gap(px(4.0))
                        .children(rows),
                )
            });
        bar.child(font)
            .child(step_to(
                "text-smaller",
                "\u{2212}",
                size.saturating_sub(step).max(min),
            ))
            .child(
                div()
                    .px(px(2.0))
                    .py(px(3.0))
                    .text_size(px(13.0))
                    .text_color(ink)
                    .child(size.to_string()),
            )
            .child(step_to("text-larger", "+", (size + step).min(max)))
            .child(picker)
    }
}

/// The pin's theme-ink sentinel in stored tool options.
const ADAPTIVE_INK: &str = "#191c1e";

/// What the text tool gives a new box.
#[derive(Clone, Debug, PartialEq)]
pub struct TextDefaults {
    pub color: Option<[u8; 3]>,
    pub size: u16,
    pub family: String,
}

impl Default for TextDefaults {
    fn default() -> Self {
        Self {
            color: None,
            size: 24,
            family: "Inter".to_owned(),
        }
    }
}

impl TextDefaults {
    /// From the pin's `toolOptions.text` preference; anything malformed keeps its default.
    pub fn from_json(v: &Value) -> Self {
        let mut out = Self::default();
        if let Some(hex) = v["color"].as_str()
            && hex != ADAPTIVE_INK
            && let Some(hex) = hex.strip_prefix('#').filter(|h| h.len() == 6)
            && let Ok(rgb) = u32::from_str_radix(hex, 16)
        {
            let [_, r, g, b] = rgb.to_be_bytes();
            out.color = Some([r, g, b]);
        }
        if let Some(size) = v["fontSize"].as_f64().filter(|s| (1.0..1000.0).contains(s)) {
            out.size = size.round() as u16;
        }
        if let Some(family) = v["fontFamily"].as_str().filter(|f| !f.is_empty()) {
            out.family = family.to_owned();
        }
        out
    }

    pub fn to_json(&self) -> Value {
        let color = self.color.map_or(ADAPTIVE_INK.to_owned(), |[r, g, b]| {
            format!("#{r:02x}{g:02x}{b:02x}")
        });
        json!({ "color": color, "fontSize": self.size, "fontFamily": self.family })
    }
}
