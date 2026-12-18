mod myelin;
mod recipes;
mod surface;
mod tokens;

use gpui::{
    App, FontWeight, Global, Pixels, SharedString, Styled, Subscription, Window,
    WindowAppearance, linear_color_stop, linear_gradient, px,
};
use std::sync::Arc;

pub use myelin::{dark, light};
pub use recipes::*;
pub use surface::*;
pub use tokens::*;

use crate::Layout;

pub struct Theme {
    pub name: &'static str,
    pub dark: bool,
    pub tokens: Tokens,
    pub recipes: Recipes,
}

struct CurrentTheme(Arc<Theme>);
impl Global for CurrentTheme {}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ColorMode {
    Light,
    Dark,
    System,
}

struct FollowAppearance {
    _sub: Option<Subscription>,
}
impl Global for FollowAppearance {}

impl Theme {
    pub fn get(cx: &App) -> Arc<Theme> {
        cx.global::<CurrentTheme>().0.clone()
    }

    pub fn install(cx: &mut App) {
        cx.set_global(CurrentTheme(Arc::new(light())));
        crate::focus::install(cx);
    }

    pub fn set(theme: Arc<Theme>, cx: &mut App) {
        cx.set_global(CurrentTheme(theme));
        cx.refresh_windows();
    }

    fn resolve(mode: ColorMode, appearance: WindowAppearance) -> Theme {
        match mode {
            ColorMode::Light => light(),
            ColorMode::Dark => dark(),
            ColorMode::System => match appearance {
                WindowAppearance::Dark | WindowAppearance::VibrantDark => dark(),
                _ => light(),
            },
        }
    }

    // ponytail: one appearance subscription per app, kept for the window that last set the color mode.
    pub fn set_color_mode(mode: ColorMode, window: &mut Window, cx: &mut App) {
        Self::set(Arc::new(Self::resolve(mode, window.appearance())), cx);
        let follow = (mode == ColorMode::System).then(|| {
            window.observe_window_appearance(move |window, cx| {
                Self::set(Arc::new(Self::resolve(mode, window.appearance())), cx)
            })
        });
        cx.set_global(FollowAppearance { _sub: follow });
    }

    pub fn space(&self, layout: Layout) -> &Space {
        if layout.comfortable() {
            &self.tokens.comfortable
        } else {
            &self.tokens.space
        }
    }
}

impl Theme {
    pub fn font(&self, f: FontFamily) -> SharedString {
        match f {
            FontFamily::Ui => self.tokens.fonts.ui.clone(),
            FontFamily::Heading => self.tokens.fonts.heading.clone(),
            FontFamily::Mono => self.tokens.fonts.mono.clone(),
        }
    }

    pub fn text<S: Styled>(&self, s: S, t: &TextStyle) -> S {
        let mut s = s
            .font_family(self.font(t.family))
            .text_size(t.size)
            .font_weight(t.weight)
            .text_color(t.color);
        if matches!(t.family, FontFamily::Mono) {
            // JetBrains Mono's `calt` ligature lookups made shaping the per-frame stats line ~9 ms on iPad (debug); UI numbers don't need them.
            s = s.font_features(gpui::FontFeatures::disable_ligatures());
        }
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
            Fill::Vertical(a, b) => s.bg(linear_gradient(
                0.,
                linear_color_stop(*a, 0.),
                linear_color_stop(*b, 1.),
            )),
        };
        s = s
            .border(f.border.width)
            .border_color(f.border.color)
            .shadow(f.shadows.iter().map(Shadow::to_gpui).collect());
        if f.border.style == LineStyle::Dashed {
            s = s.border_dashed();
        }
        s
    }

    pub fn look<S: Styled>(&self, s: S, l: &Look) -> S {
        self.text(Self::surface(s, &l.surface), &l.text)
    }

    /// Fades fill, border and opacity changes; the element needs a stable id.
    pub fn fade(
        el: gpui::Stateful<gpui::Div>,
        motion: &gpui::Motion,
    ) -> gpui::Stateful<gpui::Div> {
        gpui::InteractiveElement::transitions(el, |t| {
            t.bg(motion.clone())
                .border_color(motion.clone())
                .text_color(motion.clone())
                .opacity(motion.clone())
                .transform(motion.clone())
        })
    }

    pub fn state<S: Styled>(s: S, l: &Look) -> S {
        Self::paint(s, &l.surface).text_color(l.text.color)
    }
}
