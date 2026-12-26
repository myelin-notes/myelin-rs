use std::time::Duration;

use gpui::{
    Animated, AnyElement, App, Div, ElementId, Motion, Stateful, Styled, Window, div, point,
    prelude::*, px,
};

use crate::Theme;

/// What a presence child is told: `live` is false while it exits (disable actions), `t` is 0 closed to 1 open.
pub struct PresenceState {
    pub live: bool,
    pub t: f32,
}

impl PresenceState {
    pub fn pop<E: Styled>(&self, el: E) -> E {
        EnterAnimation::Pop.apply(el, self.t)
    }

    pub fn rise<E: Styled>(&self, el: E) -> E {
        EnterAnimation::Rise.apply(el, self.t)
    }
}

/// How an element arrives, each matching one of the artifact's keyframes.
#[derive(Clone, Copy)]
pub enum EnterAnimation {
    /// Menus and floating bars: fade, 4px down, 2% grow.
    Pop,
    /// Dialogs: fade and 8px up.
    Rise,
    /// Option panels and tooltips: fade and a sideways slide.
    Slide(f32),
    Fade,
}

impl EnterAnimation {
    fn apply<E: Styled>(self, el: E, t: f32) -> E {
        let k = 1.0 - t;
        match self {
            EnterAnimation::Pop => el
                .translate(point(px(0.), px(-4.0 * k)))
                .scale(1.0 - 0.02 * k),
            EnterAnimation::Rise => el.translate(point(px(0.), px(8.0 * k))),
            EnterAnimation::Slide(dx) => el.translate(point(px(dx * k), px(0.))),
            EnterAnimation::Fade => el,
        }
    }

    fn motion(self, th: &Theme) -> Motion {
        let m = &th.tokens.motion;
        match self {
            EnterAnimation::Pop => m.pop.clone(),
            EnterAnimation::Rise => m.rise.clone(),
            EnterAnimation::Slide(_) => m.panel.clone(),
            EnterAnimation::Fade => m.fade.clone(),
        }
    }
}

struct Sample {
    value: f32,
    active: bool,
}

fn sample(id: ElementId, open: bool, motion: Motion, window: &mut Window, cx: &App) -> Sample {
    let (goal, now) = (if open { 1.0 } else { 0.0 }, cx.background_executor().now());
    let s = window.with_global_id(id, |gid, window| {
        window.with_element_state(gid, |state: Option<Animated<f32, _>>, _| {
            let mut a = state.unwrap_or_else(|| Animated::new(0.0, motion.clone()));
            if cx.reduce_motion() {
                a.jump_to(goal);
            } else {
                a.set(goal, motion, now);
            }
            (a.sample(now), a)
        })
    });
    if s.is_active {
        window.request_animation_frame();
    }
    Sample {
        value: s.value,
        active: s.is_active,
    }
}

/// Animates `el` in when it first mounts; it has no exit, like the artifact's menus and panels.
pub fn enter<E: Styled>(
    el: E,
    id: impl Into<ElementId>,
    kind: EnterAnimation,
    th: &Theme,
    window: &mut Window,
    cx: &App,
) -> E {
    let s = sample(id.into(), true, kind.motion(th), window, cx);
    kind.apply(el.opacity(s.value), s.value)
}

/// `enter` with `EnterAnimation::Rise` held back by `delay`, for the items of a list that arrive in turn.
pub fn enter_after<E: Styled>(
    el: E,
    id: impl Into<ElementId>,
    delay: Duration,
    th: &Theme,
    window: &mut Window,
    cx: &App,
) -> E {
    let rise = EnterAnimation::Rise;
    let motion = rise.motion(th).with_delay(delay);
    let s = sample(id.into(), true, motion, window, cx);
    rise.apply(el.opacity(s.value), s.value)
}

/// Keeps `build`'s element mounted while it fades out, and returns `None` once settled closed. Decided at build time; frames are requested only while animating.
pub fn presence(
    id: impl Into<ElementId>,
    open: bool,
    th: &Theme,
    window: &mut Window,
    cx: &App,
    build: impl FnOnce(PresenceState) -> AnyElement,
) -> Option<Stateful<Div>> {
    let id = id.into();
    let s = sample(
        id.clone(),
        open,
        th.tokens.motion.smooth.clone(),
        window,
        cx,
    );
    if !open && !s.active && s.value <= 0.0 {
        return None;
    }
    // ponytail: pointer events still reach an exiting child; callers disable its actions via `PresenceState::live`.
    Some(
        div()
            .id(id.clone())
            .absolute()
            .size_full()
            .accessibility_id(format!("{id}"))
            .opacity(s.value)
            .when(!open, |d| d.aria_hidden())
            .child(build(PresenceState {
                live: open,
                t: s.value,
            })),
    )
}
