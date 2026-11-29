use super::{ClickHandler, eid, form::check_box, marker_el};
use crate::{Layout, theme::Theme};
use gpui::{AnyElement, App, ClickEvent, Role, SharedString, Window, div, prelude::*};
use std::rc::Rc;

/// A selectable surface holding arbitrary content: a list row (`row`, the default) or a standalone card.
#[derive(IntoElement)]
pub struct Choice {
    id: SharedString,
    label: SharedString,
    selected: bool,
    card: bool,
    radio: Option<bool>,
    on_click: Option<ClickHandler>,
    children: Vec<AnyElement>,
}

impl Choice {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self { id: id.into(), label: label.into(), selected: false, card: false, radio: None, on_click: None, children: Vec::new() }
    }

    pub fn selected(mut self, s: bool) -> Self {
        self.selected = s;
        self
    }

    pub fn card(mut self) -> Self {
        self.card = true;
        self
    }

    /// Shows a radio dot before the content.
    pub fn radio(mut self) -> Self {
        self.radio = Some(false);
        self
    }

    /// Shows a radio dot after the content.
    pub fn radio_end(mut self) -> Self {
        self.radio = Some(true);
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
}

impl ParentElement for Choice {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Choice {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let on = self.selected;
        let ring = th.recipes.focus.clone();
        let base = div()
            .id(eid(&self.id))
            .role(Role::RadioButton)
            .aria_label(self.label)
            .accessibility_id(self.id)
            .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
            .relative()
            .flex()
            .items_center()
            .gap(sp.md)
            .cursor_pointer()
            .focusable()
            .tab_stop(true)
            .focus_visible_style(move |s| s.shadow(vec![gpui::BoxShadow::new(gpui::px(0.), gpui::px(0.), ring.color).spread_radius(ring.width)]));
        let body = div().flex_1().min_w_0().flex().flex_col();
        let dot = |th: &Theme| {
            self.radio.map(|_| {
                check_box(th, on, true)
                    .when(on, |e| e.child(div().size(th.recipes.check.size / 3.).rounded_full().bg(th.recipes.check.mark)))
            })
        };
        let el = if self.card {
            let f = &th.recipes.field.surface;
            let hover = f.hover.clone();
            Theme::surface(base.p(sp.md), if on { &f.focus } else { &f.rest })
                .when(!on, |e| e.hover_style(move |s| Theme::paint(s, &hover)))
        } else {
            let r = &th.recipes.row;
            let look = if on { &r.item.selected } else { &r.item.rest };
            let hover = r.item.hover.clone();
            th.look(base.px(sp.lg).py(sp.md), look)
                .when(!on, |e| e.hover_style(move |s| Theme::state(s, &hover)))
                .when(on, |e| e.child(marker_el(&r.marker).absolute().left_0().top(sp.sm).bottom(sp.sm).h_auto()))
        };
        let end = self.radio == Some(true);
        el.when_some(self.on_click, |e, f| e.on_click(move |ev, w, cx| f(ev, w, cx)))
            .when(!end, |e| e.children(dot(&th)))
            .child(body.children(self.children))
            .when(end, |e| e.children(dot(&th)))
    }
}
