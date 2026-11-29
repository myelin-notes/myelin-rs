use crate::{Layout, theme::Theme};
use gpui::{AnyElement, AnyView, App, Context, IntoElement, Render, SharedString, Stateful, Div, Window, div, prelude::*};

struct Tip {
    label: SharedString,
    shortcut: Option<SharedString>,
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = Theme::get(cx);
        let r = &th.recipes.tooltip;
        let sp = &th.tokens.space;
        let el = Theme::surface(div().flex().items_center().gap(sp.sm).py(sp.sm - gpui::px(2.)).px(sp.md - gpui::px(2.)), &r.look.surface);
        let el = th.text(el, &r.look.text);
        el.child(self.label.clone()).when_some(self.shortcut.clone(), |e, k| {
            e.child(th.look(div().px(sp.xs + gpui::px(1.)), &r.kbd).child(k))
        })
    }
}

/// Pointer-only: touch layouts never show tooltips.
pub(crate) fn attach(el: Stateful<Div>, label: SharedString, shortcut: Option<SharedString>, layout: Layout) -> AnyElement {
    if layout.touch() {
        return el.into_any_element();
    }
    el.tooltip(move |_, cx: &mut App| -> AnyView { cx.new(|_| Tip { label: label.clone(), shortcut: shortcut.clone() }).into() })
        .into_any_element()
}

pub trait TooltipExt: Sized {
    fn tip(self, label: impl Into<SharedString>, shortcut: Option<&'static str>, cx: &App) -> AnyElement;
}

impl TooltipExt for Stateful<Div> {
    fn tip(self, label: impl Into<SharedString>, shortcut: Option<&'static str>, cx: &App) -> AnyElement {
        attach(self, label.into(), shortcut.map(Into::into), Layout::get(cx))
    }
}
