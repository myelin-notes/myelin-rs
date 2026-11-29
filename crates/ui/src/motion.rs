use crate::theme::Theme;
use gpui::{Animation, AnimationExt, ElementId, IntoElement, Styled, ease_out_quint};
use std::time::Duration;

pub enum Enter {
    Below,
    Fade,
}

/// One short ease-out on mount, keyed by `id` so it runs once per open; stops scheduling frames when done.
pub fn enter<E: Styled + IntoElement + 'static>(el: E, id: impl Into<ElementId>, how: Enter, theme: &Theme) -> impl IntoElement {
    let m = &theme.tokens.motion;
    let slide = m.slide;
    el.with_animation(id, Animation::new(Duration::from_millis(m.base_ms)).with_easing(ease_out_quint()), move |el, t| {
        let el = el.opacity(t);
        let rest = 1. - t;
        match how {
            Enter::Fade => el,
            Enter::Below => el.mt(slide * rest),
        }
    })
}

/// Fades out over `fast_ms`; the host drops the element when it ends.
pub fn exit<E: Styled + IntoElement + 'static>(el: E, id: impl Into<ElementId>, theme: &Theme) -> impl IntoElement {
    el.with_animation(id, Animation::new(Duration::from_millis(theme.tokens.motion.fast_ms)).with_easing(ease_out_quint()), |el, t| el.opacity(1. - t))
}
