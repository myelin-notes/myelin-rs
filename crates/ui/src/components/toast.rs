use crate::{
    Layout,
    motion::{self, Enter},
    overlay::{self, Toast, Tone},
    theme::Theme,
};
use gpui::{AnyElement, Role, StatefulInteractiveElement as _, div, prelude::*};

pub(crate) fn render(t: &Toast, seq: u64, closing: bool, th: &Theme, layout: Layout) -> AnyElement {
    let r = &th.recipes.toast;
    let sp = th.space(layout);
    let mut marker = r.marker.clone();
    marker.color = match t.tone {
        Tone::Error => r.error,
        Tone::Success => r.success,
        Tone::Info => r.info,
    };
    let id = t.id.clone();
    let action = t.action.clone();
    let el = div()
        .id(gpui::SharedString::from(format!("{}.toast", t.id)))
        .role(Role::Status)
        .aria_label(t.message.clone())
        .aria_live(gpui::accesskit::Live::Polite)
        .accessibility_id(t.id.clone())
        .flex()
        .items_center()
        .gap(sp.md)
        .py(sp.md - gpui::px(2.))
        .px(sp.md);
    let el = if closing { el.aria_hidden() } else { el.occlude() };
    let el = Theme::surface(el, &r.surface);
    let el = el
        .child(super::marker_el(&marker))
        .child(th.text(div().flex_1(), &r.text).child(t.message.clone()))
        .when_some(action.filter(|_| !closing), |e, (label, run)| {
            let btn_id = gpui::SharedString::from(format!("{id}.action"));
            let dismiss = id.clone();
            e.child(
                th.text(div(), &r.action)
                    .id(btn_id.clone())
                    .role(Role::Button)
                    .aria_label(label.clone())
                    .accessibility_id(btn_id)
                    .cursor_pointer()
                    .px(sp.xs)
                    .on_click(move |_, window, cx| {
                        run(window, cx);
                        overlay::dismiss_toast(window, cx, &dismiss);
                    })
                    .child(label),
            )
        });
    if closing {
        motion::exit(el, ("toast-out", seq as usize), th).into_any_element()
    } else {
        motion::enter(el, ("toast", seq as usize), Enter::Below, th).into_any_element()
    }
}
