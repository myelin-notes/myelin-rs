use std::{rc::Rc, time::Duration};

use gpui::{
    App, Global, IntoElement, Role, SharedString, Window, accesskit::Live, div, prelude::*, px,
};

use crate::{Layout, Theme, icons};

const LIFETIME: Duration = Duration::from_millis(3200);

type Action = (SharedString, Rc<dyn Fn(&mut Window, &mut App)>);

struct Toast {
    id: u64,
    text: SharedString,
    glyph: &'static str,
    error: bool,
    action: Option<Action>,
}

#[derive(Default)]
struct Toasts {
    next: u64,
    list: Vec<Toast>,
}

impl Global for Toasts {}

pub fn toast(text: impl Into<SharedString>, glyph: &'static str, cx: &mut App) {
    push(text.into(), glyph, false, None, cx);
}

/// Stays until closed, since an error the user missed is lost.
pub fn toast_error(text: impl Into<SharedString>, cx: &mut App) {
    push(text.into(), icons::CIRCLE_ALERT, true, None, cx);
}

/// Stays until closed or acted on, so the action can't vanish mid-reach. Returns the id `dismiss` takes.
pub fn toast_action(
    text: impl Into<SharedString>,
    glyph: &'static str,
    label: impl Into<SharedString>,
    run: impl Fn(&mut Window, &mut App) + 'static,
    cx: &mut App,
) -> u64 {
    push(
        text.into(),
        glyph,
        false,
        Some((label.into(), Rc::new(run))),
        cx,
    )
}

fn push(
    text: SharedString,
    glyph: &'static str,
    error: bool,
    action: Option<Action>,
    cx: &mut App,
) -> u64 {
    let t = cx.default_global::<Toasts>();
    let id = t.next;
    t.next += 1;
    let sticky = error || action.is_some();
    t.list.push(Toast {
        id,
        text,
        glyph,
        error,
        action,
    });
    cx.refresh_windows();
    if !sticky {
        cx.spawn(async move |cx| {
            cx.background_executor().timer(LIFETIME).await;
            cx.update(|cx| dismiss_toast(id, cx));
        })
        .detach();
    }
    id
}

pub fn dismiss_toast(id: u64, cx: &mut App) {
    cx.default_global::<Toasts>().list.retain(|t| t.id != id);
    cx.refresh_windows();
}

/// The bottom-right stack; mount it last in the window's root so it sits above everything.
pub fn toasts(window: &mut Window, cx: &mut App) -> impl IntoElement {
    let th = Theme::get(cx);
    let layout = Layout::get(cx);
    let r = &th.recipes.toast;
    let close_label = crate::t!(cx, common.close);
    let rows: Vec<_> = cx
        .try_global::<Toasts>()
        .map_or(&[][..], |t| &t.list)
        .iter()
        .map(|t| (t.id, t.text.clone(), t.glyph, t.error, t.action.clone()))
        .collect();
    let items = rows.into_iter().map(|(id, text, glyph, error, action)| {
        let (role, live) = if error {
            (Role::Alert, Live::Assertive)
        } else {
            (Role::Status, Live::Polite)
        };
        let el = crate::enter(
            crate::named(div(), role, ("toast", id), text.clone()).aria_live(live),
            ("toast", id),
            crate::EnterAnimation::Rise,
            &th,
            window,
            cx,
        );
        let action_el = action.map(|(label, run)| {
            crate::button(("toast-action", id), label, false, &th)
                .h(px(28.))
                .px(px(10.))
                .flex()
                .items_center()
                .on_click(move |_, w, cx| {
                    run(w, cx);
                    dismiss_toast(id, cx);
                })
        });
        let sticky = error || action_el.is_some();
        let close = sticky.then(|| {
            crate::mini_button(
                ("toast-close", id),
                close_label.clone(),
                icons::CLOSE,
                false,
                &th,
                layout,
            )
            .on_click(move |_, _, cx| dismiss_toast(id, cx))
        });
        th.text(
            Theme::surface(
                el.occlude()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .min_h(px(44.))
                    .max_w(px(340.))
                    .pl(px(14.))
                    .pr(px(10.))
                    .py(px(9.)),
                &r.surface,
            ),
            &r.text,
        )
        .child(crate::icon(
            glyph,
            px(15.),
            if error { r.error } else { r.success },
        ))
        .child(div().flex_1().child(text))
        .children(action_el)
        .children(close)
    });
    div()
        .absolute()
        .right(px(20.))
        .bottom(px(20.))
        .flex()
        .flex_col()
        .items_end()
        .gap(px(8.))
        .children(items)
}
