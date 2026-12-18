use std::{cell::Cell, rc::Rc};
use web_time::{Duration, Instant};

use gpui::{
    AccessibleAction, App, Bounds, Div, ElementId, Empty, MouseButton, Pixels, Role,
    ScrollHandle, SharedString, Stateful, Window, accesskit::ActionData, canvas, div, point,
    prelude::*, px,
};

use crate::Theme;

const WIDTH: f32 = 10.;
const INSET: f32 = 3.;
pub const MIN_THUMB: f32 = 24.;
const HOLD: Duration = Duration::from_millis(900);
const FADE: Duration = Duration::from_millis(300);

struct ScrollDrag(ElementId);

#[derive(Default)]
struct State {
    bounds: Cell<Bounds<Pixels>>,
    grab: Cell<Option<f32>>,
    hover: Cell<bool>,
    seen: Cell<f32>,
    active_at: Cell<Option<Instant>>,
}

/// Thumb `(top, len)` along a track of `track` px; `scroll` is how far the content has moved (0..=max).
pub fn thumb(track: f32, viewport: f32, max: f32, scroll: f32) -> Option<(f32, f32)> {
    if max <= 0. || viewport <= 0. || track <= 0. {
        return None;
    }
    let len = (track * viewport / (viewport + max)).clamp(MIN_THUMB.min(track), track);
    Some(((track - len) * (scroll / max).clamp(0., 1.), len))
}

pub fn scroll_for(top: f32, track: f32, len: f32, max: f32) -> f32 {
    let travel = track - len;
    if travel <= 0. {
        0.
    } else {
        (top / travel).clamp(0., 1.) * max
    }
}

/// An overlay scrollbar for `handle`'s container; put it in a `relative` parent beside the scroller. Returns nothing while the content fits.
pub fn scrollbar(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    handle: &ScrollHandle,
    th: &Theme,
    window: &mut Window,
    cx: &App,
) -> Option<Stateful<Div>> {
    let id: ElementId = id.into();
    let st = window.with_global_id(id.clone(), |gid, window| {
        window.with_element_state(gid, |s: Option<Rc<State>>, _| {
            let s = s.unwrap_or_default();
            (s.clone(), s)
        })
    });
    let (viewport, max, scroll) = (
        handle.bounds().size.height.as_f32(),
        handle.max_offset().y.as_f32(),
        -handle.offset().y.as_f32(),
    );
    let auto_hide = cx.should_auto_hide_scrollbars();
    let now = cx.background_executor().now();
    let moving = (scroll - st.seen.replace(scroll)).abs() > 0.5
        || st.hover.get()
        || st.grab.get().is_some();
    if moving {
        st.active_at.set(Some(now));
    }
    let alpha = match (auto_hide, st.active_at.get()) {
        (false, _) => 1.,
        (true, None) => 0.,
        (true, Some(at)) => {
            let idle = now.saturating_duration_since(at);
            if idle < HOLD {
                1.
            } else if cx.reduce_motion() {
                0.
            } else {
                1. - (idle - HOLD).as_secs_f32() / FADE.as_secs_f32()
            }
        }
    }
    .clamp(0., 1.);
    if auto_hide && alpha > 0. && !moving {
        window.request_animation_frame();
    }

    let track = st.bounds.get().size.height.as_f32();
    let (top, len) = thumb(
        if track > 0. { track } else { viewport },
        viewport,
        max,
        scroll,
    )?;
    let on_scroll = {
        let handle = handle.clone();
        move |to: f32, window: &mut Window| {
            handle.set_offset(point(handle.offset().x, px(-to.clamp(0., max))));
            window.refresh();
        }
    };

    let (down, drag, hover) = (st.clone(), st.clone(), st.clone());
    let (by_a11y, set) = (on_scroll.clone(), on_scroll.clone());
    let el = crate::named(div(), Role::ScrollBar, id.clone(), label)
        .aria_numeric_value(f64::from(scroll / max))
        .aria_min_numeric_value(0.)
        .aria_max_numeric_value(1.);
    let el = el.on_a11y_action(AccessibleAction::SetValue, move |data, w, _| {
        if let Some(ActionData::NumericValue(v)) = data {
            by_a11y((*v as f32).clamp(0., 1.) * max, w);
        }
    });
    let drag_id = id.clone();
    Some(
        el.absolute()
            .top_0()
            .right_0()
            .bottom_0()
            .w(px(WIDTH))
            .opacity(alpha)
            .child(
                canvas(move |b, _, _| st.bounds.set(b), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .top(px(top))
                    .left(px(INSET))
                    .w(px(WIDTH - 2. * INSET))
                    .h(px(len))
                    .rounded_full()
                    .bg(th.tokens.palette.border_strong),
            )
            .on_hover(move |h, w, cx| {
                hover.hover.set(*h);
                hover.active_at.set(Some(cx.background_executor().now()));
                w.refresh();
            })
            .on_mouse_down(MouseButton::Left, move |e, w, _| {
                let b = down.bounds.get();
                let (track, y) = (b.size.height.as_f32(), (e.position.y - b.top()).as_f32());
                let Some((t, len)) = thumb(track, viewport, max, scroll) else {
                    return;
                };
                if y >= t && y <= t + len {
                    down.grab.set(Some(y - t));
                } else {
                    down.grab.set(None);
                    set(scroll + if y < t { -viewport } else { viewport }, w);
                }
            })
            .on_drag(ScrollDrag(id), |_, _, _, cx| cx.new(|_| Empty))
            .on_drag_move::<ScrollDrag>(move |e, w, cx| {
                if e.drag(cx).0 != drag_id {
                    return;
                }
                let Some(grab) = drag.grab.get() else { return };
                let b = drag.bounds.get();
                let track = b.size.height.as_f32();
                if let Some((_, len)) = thumb(track, viewport, max, 0.) {
                    on_scroll(
                        scroll_for(
                            (e.event.position.y - b.top()).as_f32() - grab,
                            track,
                            len,
                            max,
                        ),
                        w,
                    );
                }
            }),
    )
}
