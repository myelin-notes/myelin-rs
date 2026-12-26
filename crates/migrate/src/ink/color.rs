use crate::{Cx, What};
use myelin_core::{block::Id, stroke::HIGHLIGHT};
use svgtypes::Color;

/// The one colour string Tauri redraws in the theme's ink.
const THEME_INK: &str = "#191c1e";
const HIGHLIGHT_ALPHA: f64 = 0.3;

/// The stroke colour byte for a CSS colour, with the highlight bit for alpha 0.3.
/// `None` when the element has to be skipped; the reason is noted.
pub(crate) fn css(cx: &mut Cx, element: impl Into<Option<Id>>, text: &str) -> Option<u8> {
    let element = element.into();
    if text.eq_ignore_ascii_case(THEME_INK) {
        return Some(0);
    }
    let Some(([r, g, b], alpha)) = parse(text) else {
        // Canvas would keep whatever it last filled with, so there is nothing to reproduce.
        cx.note(element, What::Repaired("color"));
        return Some(cx.color([0, 0, 0, 255]));
    };
    // The palette entry is opaque: the highlight bit alone supplies the 0.3.
    let bit = if alpha == 1. {
        0
    } else if (alpha - HIGHLIGHT_ALPHA).abs() <= 1. / 255. {
        HIGHLIGHT
    } else {
        cx.note(element, What::Undecided("color alpha"));
        return None;
    };
    Some(cx.color([r, g, b, 255]) | bit)
}

/// `css` for text, which has no transparency. `None` when it shows the colour around it instead.
pub(crate) fn css_opaque(
    cx: &mut Cx,
    element: impl Into<Option<Id>>,
    text: &str,
) -> Option<u8> {
    if text.eq_ignore_ascii_case(THEME_INK) {
        return Some(0);
    }
    let Some(([r, g, b], alpha)) = parse(text) else {
        // shortcut: only the syntax svgtypes knows. Add oklch() and color() if documents use them.
        let known = !text.contains('(');
        cx.note(
            element,
            if known {
                What::Repaired("color")
            } else {
                What::Undecided("color syntax")
            },
        );
        return None;
    };
    if alpha != 1. {
        cx.note(element, What::Undecided("text color alpha"));
    }
    Some(cx.color([r, g, b, 255]))
}

/// sRGB and alpha in 0..=1.
fn parse(text: &str) -> Option<([u8; 3], f64)> {
    let text = text.trim();
    let (rgb, alpha) = match split_alpha(text) {
        Some((opaque, alpha)) => (opaque.parse::<Color>().ok()?, Some(alpha)),
        None => (text.parse::<Color>().ok()?, None),
    };
    let alpha = alpha.unwrap_or(f64::from(rgb.alpha) / 255.);
    Some(([rgb.red, rgb.green, rgb.blue], alpha))
}

/// svgtypes knows neither `rgb(r g b / a)` nor a percentage alpha, so a function's alpha is read here.
fn split_alpha(text: &str) -> Option<(String, f64)> {
    let (name, rest) = text.split_once('(')?;
    let mut parts = rest
        .strip_suffix(')')?
        .split(|c: char| c == ',' || c == '/' || c.is_ascii_whitespace())
        .filter(|part| !part.is_empty());
    let [a, b, c, alpha] = std::array::from_fn(|_| parts.next());
    let (a, b, c, alpha) = (a?, b?, c?, alpha?);
    if parts.next().is_some() {
        return None;
    }
    let (number, unit) = match alpha.strip_suffix('%') {
        Some(number) => (number, 100.),
        None => (alpha, 1.),
    };
    let alpha = number.parse::<f64>().ok().filter(|v| v.is_finite())?;
    Some((format!("{name}({a},{b},{c})"), (alpha / unit).clamp(0., 1.)))
}
