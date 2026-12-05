use gpui::{Animated, AnyElement, App, ElementId, Pixels, Stateful, Div, Window, div, prelude::*};

use crate::Theme;

/// What a presence child is told: `live` is false while it exits (disable actions); `slide` is the remaining downward offset.
pub struct Phase {
    pub live: bool,
    pub slide: Pixels,
}

/// Keeps `build`'s element mounted while it fades out, and returns `None` once settled closed. Decided at build time; frames are requested only while animating.
pub fn presence(id: impl Into<ElementId>, open: bool, th: &Theme, window: &mut Window, cx: &App, build: impl FnOnce(Phase) -> AnyElement) -> Option<Stateful<Div>> {
    let id = id.into();
    let motion = th.tokens.motion.smooth.clone();
    let (goal, now) = (if open { 1.0 } else { 0.0 }, cx.background_executor().now());
    let sample = window.with_global_id(id.clone(), |gid, window| {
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
    if !open && !sample.is_active && sample.value <= 0.0 {
        return None;
    }
    if sample.is_active {
        window.request_animation_frame();
    }
    let slide = th.tokens.motion.slide * (1.0 - sample.value);
    // ponytail: pointer events still reach an exiting child; callers disable its actions via `Phase::live`.
    Some(div().id(id.clone()).absolute().size_full().accessibility_id(format!("{id}")).opacity(sample.value).when(!open, |d| d.aria_hidden()).child(build(Phase { live: open, slide })))
}
