use gpui::{AnyElement, App, Div, ElementId, IntoElement, Role, SharedString, div, prelude::*};
use ui::{Layout, Theme, section_label};

/// The popover (or, on a phone, bottom sheet) surface that tool panels and chips open in.
pub fn frame(sheet: bool, id: &SharedString, label: &'static str, body: impl IntoElement, cx: &App) -> AnyElement {
    let th = Theme::get(cx);
    let sp = th.space(Layout::get(cx));
    let surface = if sheet { &th.recipes.sheet.surface } else { &th.recipes.popover };
    let el = Theme::surface(div().p(sp.lg).flex().flex_col().gap(sp.md), surface)
        .id(ElementId::from(id.clone()))
        .role(Role::Dialog)
        .aria_label(label)
        .accessibility_id(id.clone());
    (if sheet { el.w_full() } else { el }).child(body).into_any_element()
}

pub fn labelled(label: &'static str, th: &Theme, body: impl IntoElement) -> Div {
    let sp = &th.tokens.space;
    div().flex().flex_col().gap(sp.sm).child(section_label(label, th)).child(body)
}
